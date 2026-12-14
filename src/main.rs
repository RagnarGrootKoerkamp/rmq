use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::{env, io};

use clap::{Parser, Subcommand};
use mem_dbg::{MemSize, SizeFlags};
use rmq::base::{RMQ, RMQFamily};
use rmq::benchmarking::{
    DistStatistics, run_benchmarks, run_dfs_benchmark, run_random_path_benchmark, time_queries,
    time_queries_interleaved,
};
use rmq::data::{Input, RMQValue, RangeDistribution, get_random_permutation, get_rng};
use rmq::*;

use serde::Serialize;

#[cfg(target_os = "macos")]
fn prefer_performance_cores() {
    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
    }
    const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;
    unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0) };
}

/// Only sizes in [min_n, max_n] are benchmarked
fn run_family_sweepn<T: RMQValue, F: RMQFamily<T>>(
    out: &mut impl Write,
    dist: RangeDistribution,
    min_n: usize,
    max_n: usize,
    seed: u64,
) -> std::io::Result<()> {
    let mut last_min = true;
    // Tenth-of-a-decade steps: 1000, 1259, 1585, ...
    for i in 20.. {
        let n = 10f64.powf(i as f64 / 10.0).round() as usize;
        if n > max_n && !last_min {
            break;
        }
        if n < min_n {
            continue;
        } else {
            last_min = false;
        }
        let Some(res) = run_benchmarks::<T, F>(
            dist,
            n,
            true,
            &get_random_permutation(&mut get_rng(seed), n),
            true,
        ) else {
            break;
        };
        write_result(out, Some(seed), &res)?;
    }
    Ok(())
}

fn run_family_fixed<T: RMQValue, F: RMQFamily<T>>(
    out: &mut impl Write,
    dist: RangeDistribution,
    genome_lcp: &[T],
    seed: Option<u64>,
) -> std::io::Result<()> {
    eprintln!(
        "run_family_fixed::<{}, {}>({:?}, seed={:?})",
        std::any::type_name::<T>(),
        std::any::type_name::<F>(),
        dist,
        seed
    );
    let res = run_benchmarks::<T, F>(dist, genome_lcp.len(), false, genome_lcp, false).unwrap();
    write_result(out, seed, &res)
}

/// Writes one result as a JSONL line, led by `seed`: the data seed, or `None` (omitted) for
/// file inputs, which don't depend on it. Flushes, so finished results survive if a later run
/// crashes.
fn write_result<R: Serialize>(out: &mut impl Write, seed: Option<u64>, res: &R) -> io::Result<()> {
    #[derive(Serialize)]
    struct Line<'a, R> {
        #[serde(skip_serializing_if = "Option::is_none")]
        seed: Option<u64>,
        #[serde(flatten)]
        result: &'a R,
    }
    serde_json::to_writer(&mut *out, &Line { seed, result: res })?;
    out.write_all(b"\n")?;
    out.flush()
}

/// `for_each!(B in [8, 16] { run_family::<u32, Fam<B, B>>(...)?; })`
/// runs the body once per value, with `B` bound as a `const usize`.
macro_rules! for_each {
    ($name:ident in [$($v:expr),+ $(,)?] $body:block) => {
        $( { const $name: usize = $v; $body } )+
    };
}

trait RMQVisitor<T: RMQValue> {
    fn visit<F: RMQFamily<T>>(&mut self) -> io::Result<()>;
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum VisitKey {
    All,
    Compact,
    Fast,
    External,
    Experiment,
}

fn visit_by_key<T: RMQValue>(v: &mut impl RMQVisitor<T>, key: VisitKey) -> io::Result<()> {
    match key {
        VisitKey::All => {
            v.visit::<IndexSparseTableFamily>()?;
            v.visit::<PackedIndexSparseTableFamily>()?;

            v.visit::<OffsetSparseTableFamily>()?;

            v.visit::<RMQTreeFamily>()?;

            for_each!(B in [8, 16, 32, 64] { v.visit::<StridedIndexSparseTableFamily<B>>()?; });
            for_each!(B in [8, 16, 32, 64] { v.visit::<StridedIndexAffixMasksSparseTableFamily<B>>()?; });
            for_each!(B in [8, 16, 32, 64] { v.visit::<BitBlocksSparseTableFamily<B>>()?; });

            v.visit::<SparseTableCartesianBlocksFamily>()?;
            v.visit::<SparseTable3Family>()?;
        }
        VisitKey::Compact => {
            v.visit::<RMQTreeFamily>()?;

            for_each!(B in [8, 16, 32, 64] { v.visit::<StridedIndexSparseTableFamily<B>>()?; });
            for_each!(B in [8, 16, 32, 64] { v.visit::<StridedIndexAffixMasksSparseTableFamily<B>>()?; });
            for_each!(B in [8, 16, 32, 64] { v.visit::<BitBlocksSparseTableFamily<B>>()?; });

            v.visit::<SparseTableCartesianBlocksFamily>()?;
            v.visit::<SparseTable3Family>()?;
        }
        VisitKey::Fast => {
            v.visit::<IndexSparseTableFamily>()?;
            v.visit::<PackedIndexSparseTableFamily>()?;
            v.visit::<ValueSparseTableFamily>()?;
            v.visit::<FastValueSparseTableFamily>()?;
            v.visit::<FanoutValueSparseTableFamily>()?;
            v.visit::<OffsetSparseTableFamily>()?;
        }
        VisitKey::External => {
            v.visit::<BbSTFamily<6>>()?;
            v.visit::<BbSTFamily<9>>()?;
            v.visit::<BbST2Family<9, 6>>()?;
            v.visit::<BbST2Family<12, 8>>()?;

            for_each!(B in [64, 512, 4096] { v.visit::<StridedIndexSparseTableFamily<B>>()?; });
            for_each!(B in [32, 64, 512, 4096] { v.visit::<StridedIndexAffixMasksSparseTableFamily<B>>()?; });
            v.visit::<StridedIndexMinHeapSparseTableFamily<32>>()?;

            //for_each!(E in [64, 128, 256, 512, 1024, 2048] { v.visit::<FLRMQFamily<E>>()?; });

            for_each!(L in [248, 252, 496] { v.visit::<HybridBTreeFamily<L>>()?; });

            v.visit::<CombinedFamily<512, 4096>>()?;
        }
        VisitKey::Experiment => {
            //v.visit::<BbSTFamily<6>>()?;
            //v.visit::<BbSTFamily<9>>()?;
            //v.visit::<BbST2Family<9, 6>>()?;
            //v.visit::<BbST2Family<12, 8>>()?;

            v.visit::<CombinedFamily<512, 4096>>()?;

            //for_each!(L in [248, 252, 496] { v.visit::<HybridBTreeFamily<L>>()?; });
        }
    }

    Ok(())
}

struct SizeSweep<'a, W> {
    out: &'a mut W,
    dist: RangeDistribution,
    min_n: usize,
    max_n: usize,
    seed: u64,
}

impl<W: Write> RMQVisitor<u32> for SizeSweep<'_, W> {
    fn visit<F: RMQFamily<u32>>(&mut self) -> std::io::Result<()> {
        eprintln!(
            "SizeSweep::<{}, {}>({:?}, n=[{}, {}], seed={})",
            std::any::type_name::<u32>(),
            std::any::type_name::<F>(),
            self.dist,
            self.min_n,
            self.max_n,
            self.seed
        );
        run_family_sweepn::<u32, F>(self.out, self.dist, self.min_n, self.max_n, self.seed)
    }
}

struct FixedRun<'a, W, T> {
    out: &'a mut W,
    dist: RangeDistribution,
    data: &'a [T],
    seed: Option<u64>,
}

impl<W: Write, T: RMQValue> RMQVisitor<T> for FixedRun<'_, W, T> {
    fn visit<F: RMQFamily<T>>(&mut self) -> std::io::Result<()> {
        eprintln!(
            "FixedRun::<{}, {}>({:?}, n={})",
            std::any::type_name::<T>(),
            std::any::type_name::<F>(),
            self.dist,
            self.data.len()
        );
        run_family_fixed::<T, F>(self.out, self.dist, self.data, self.seed)
    }
}

struct RangesRun<'a, W> {
    out: &'a mut W,
    data: &'a [u32],
    seed: Option<u64>,
}

impl<W: Write> RMQVisitor<u32> for RangesRun<'_, W> {
    fn visit<F: RMQFamily<u32>>(&mut self) -> std::io::Result<()> {
        eprintln!(
            "RangesRun::<{}, {}>(n={}, seed={:?})",
            std::any::type_name::<u32>(),
            std::any::type_name::<F>(),
            self.data.len(),
            self.seed
        );
        run_ranges_once::<F>(self.out, self.data, self.seed)
    }
}

struct RangesInterleavedRun<'a, W> {
    out: &'a mut W,
    data: &'a [u32],
    seed: Option<u64>,
}

impl<W: Write> RMQVisitor<u32> for RangesInterleavedRun<'_, W> {
    fn visit<F: RMQFamily<u32>>(&mut self) -> std::io::Result<()> {
        eprintln!(
            "RangesInterleavedRun::<{}, {}>(n={}, seed={:?})",
            std::any::type_name::<u32>(),
            std::any::type_name::<F>(),
            self.data.len(),
            self.seed
        );
        run_ranges_interleaved_once::<F>(self.out, self.data, self.seed)
    }
}

struct DFSRun<'a, W, T> {
    out: &'a mut W,
    data: &'a [T],
    seed: Option<u64>,
}

impl<W: Write, T: RMQValue> RMQVisitor<T> for DFSRun<'_, W, T> {
    fn visit<F: RMQFamily<T>>(&mut self) -> std::io::Result<()> {
        eprintln!(
            "DFSRun::<{}, {}>(n={}, seed={:?})",
            std::any::type_name::<T>(),
            std::any::type_name::<F>(),
            self.data.len(),
            self.seed
        );
        let res = run_dfs_benchmark::<T, F>(self.data.len(), false, self.data).unwrap();
        write_result(self.out, self.seed, &res)
    }
}

struct RandomPathRun<'a, W, T> {
    out: &'a mut W,
    data: &'a [T],
    seed: Option<u64>,
}

impl<W: Write, T: RMQValue> RMQVisitor<T> for RandomPathRun<'_, W, T> {
    fn visit<F: RMQFamily<T>>(&mut self) -> std::io::Result<()> {
        eprintln!(
            "RandomPathRun::<{}, {}>(n={}, seed={:?})",
            std::any::type_name::<T>(),
            std::any::type_name::<F>(),
            self.data.len(),
            self.seed
        );
        let res = run_random_path_benchmark::<T, F>(self.data.len(), false, self.data).unwrap();
        write_result(self.out, self.seed, &res)
    }
}

/// Accepts plain integers or scientific notation, e.g. `1e7`.
fn parse_size(s: &str) -> Result<usize, String> {
    if let Ok(n) = s.parse::<usize>() {
        return Ok(n);
    }
    match s.parse::<f64>() {
        Ok(x) if x >= 0.0 && x.fract() == 0.0 => Ok(x as usize),
        _ => Err(format!("invalid size: {s}")),
    }
}

/// Data seeds, in the order given on the command line.
#[derive(Clone, Debug)]
struct Seeds(Vec<u64>);

/// Parses `3`, `0..5` (half-open), `0..=4`, or a comma list of these such as `0..5,10`.
fn parse_seeds(s: &str) -> Result<Seeds, String> {
    let num = |x: &str| {
        x.trim()
            .parse::<u64>()
            .map_err(|e| format!("invalid seed {x:?}: {e}"))
    };
    let mut seeds = Vec::new();
    for part in s.split(',') {
        if let Some((a, b)) = part.split_once("..=") {
            seeds.extend(num(a)?..=num(b)?);
        } else if let Some((a, b)) = part.split_once("..") {
            seeds.extend(num(a)?..num(b)?);
        } else {
            seeds.push(num(part)?);
        }
    }
    if seeds.is_empty() {
        return Err(format!("{s:?} contains no seeds"));
    }
    // A repeated seed would write the same configuration twice, which merge_runs.py refuses.
    let mut sorted = seeds.clone();
    sorted.sort_unstable();
    if let Some(w) = sorted.windows(2).find(|w| w[0] == w[1]) {
        return Err(format!("seed {} is given more than once", w[0]));
    }
    Ok(Seeds(seeds))
}

#[derive(clap::Args)]
struct SeedArgs {
    /// Data seeds to run: `3`, `0..5` (half-open), `0..=4`, or a comma list like `0..5,10`.
    /// Only the random input data depends on the seed; queries are the same for every seed.
    /// Seeds run one after another, each over all families, and every result line records its
    /// seed. Seed 0 reproduces runs from before seeds existed.
    #[arg(long = "seeds", default_value = "0", value_parser = parse_seeds)]
    seeds: Seeds,
}

impl SeedArgs {
    fn get(&self) -> &[u64] {
        &self.seeds.0
    }
}

/// Arguments of the subcommands that benchmark the selected families on one input.
#[derive(clap::Args)]
struct InputArgs {
    /// Size of the random permutation; ignored when an input file is given
    #[arg(long, default_value = "1e7", value_parser = parse_size)]
    n: usize,
    /// Input instead of a random permutation: a .u32 array, or a FASTA file (.fa, .fna, ...,
    /// optionally .gz) whose LCP array is used and cached as a .u32 file next to it
    input_file: Option<String>,
    #[arg(long)]
    visit: VisitKey,
    #[command(flatten)]
    seeds: SeedArgs,
}

impl InputArgs {
    /// File inputs don't depend on the data seed, so running several seeds over one would
    /// repeat the same benchmark; that is refused.
    fn input(&self) -> io::Result<Input> {
        let input = Input::from_args(self.input_file.as_deref(), self.n)?;
        if !input.is_random() && self.seeds.get() != [0] {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "--seeds only applies to random input: file inputs don't depend on the data seed, \
                 and queries are the same for every seed",
            ));
        }
        Ok(input)
    }
}

/// Calls `f` with the data for each seed, tagged with the seed, loading one seed's data at a
/// time. File inputs are loaded once and tagged `None`.
fn for_each_input(
    input: &Input,
    seeds: &[u64],
    mut f: impl FnMut(Option<u64>, &[u32]) -> io::Result<()>,
) -> io::Result<()> {
    if !input.is_random() {
        return f(None, &input.load(0)?);
    }
    for &seed in seeds {
        eprintln!("data seed {seed}");
        f(Some(seed), &input.load(seed)?)?;
    }
    Ok(())
}

/// Creates `<runs dir>/<name>.jsonl`. The runs dir is $BENCH_RUNS if set, otherwise the
/// data repo checked out at `runs/` in this crate.
fn create_run_file(name: &str) -> std::io::Result<BufWriter<File>> {
    let dir = match std::env::var_os("BENCH_RUNS") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("runs"),
    };
    if !dir.is_dir() {
        eprintln!(
            "runs directory {} does not exist. Clone the data repo there with\n    \
             git clone --filter=blob:none https://github.com/lcjconte/rmq-data.git {}\n\
             or set BENCH_RUNS to an existing clone.",
            dir.display(),
            dir.display(),
        );
        std::process::exit(1);
    }
    Ok(BufWriter::new(File::create(
        dir.join(format!("{name}.jsonl")),
    )?))
}

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    SweepN {
        run: String,
        /// Smallest n to benchmark
        #[arg(long, default_value = "1000", value_parser = parse_size)]
        min_n: usize,
        /// Largest n to benchmark; set equal to --min-n to run a single size
        #[arg(long, default_value = "1e7", value_parser = parse_size)]
        max_n: usize,
        #[arg(long)]
        visit: VisitKey,
        #[command(flatten)]
        seeds: SeedArgs,
    },
    /// Benchmark the selected families over range sizes 2^1 up to 2^ceil(log2 n)
    Ranges {
        run: String,
        #[command(flatten)]
        args: InputArgs,
    },
    /// Like `ranges`, but batches of the different range sizes are interleaved while timing
    RangesInterleaved {
        run: String,
        #[command(flatten)]
        args: InputArgs,
    },
    /// Benchmark the selected families on one input under each range distribution
    FixedInput {
        run: String,
        #[command(flatten)]
        args: InputArgs,
    },
    Rank {
        run: String,
    },
    DFS {
        run: String,
        #[command(flatten)]
        args: InputArgs,
    },
    /// Walk root-to-leaf paths towards uniformly random leaves of the LCP tree
    RandomPath {
        run: String,
        #[command(flatten)]
        args: InputArgs,
    },
}

fn main() -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    prefer_performance_cores();

    match Cli::parse().command {
        Command::SweepN {
            run,
            min_n,
            max_n,
            visit,
            seeds,
        } => run_main(&run, min_n, max_n, seeds.get(), visit),
        Command::Ranges { run, args } => run_ranges(&run, &args),
        Command::RangesInterleaved { run, args } => run_ranges_interleaved(&run, &args),
        Command::FixedInput { run, args } => run_fixed_input(&run, &args),
        Command::Rank { run } => run_rank(&run),
        Command::DFS { run, args } => run_dfs(&run, &args),
        Command::RandomPath { run, args } => run_random_path(&run, &args),
    }
}

fn run_dfs(run: &str, args: &InputArgs) -> io::Result<()> {
    let input = args.input()?; // before creating the run file, so a bad input leaves none
    let mut out = create_run_file(&format!("{}_dfs", run))?;
    for_each_input(&input, args.seeds.get(), |seed, data| {
        visit_by_key(
            &mut DFSRun {
                out: &mut out,
                data,
                seed,
            },
            args.visit,
        )
    })
}

fn run_random_path(run: &str, args: &InputArgs) -> io::Result<()> {
    let input = args.input()?; // before creating the run file, so a bad input leaves none
    let mut out = create_run_file(&format!("{}_random_path", run))?;
    for_each_input(&input, args.seeds.get(), |seed, data| {
        visit_by_key(
            &mut RandomPathRun {
                out: &mut out,
                data,
                seed,
            },
            args.visit,
        )
    })
}

fn run_rank(run: &str) -> io::Result<()> {
    let mut out = create_run_file(&format!("{}_random", run))?;

    let n = 10_000_000;
    let seed = 0;
    let data: Vec<u32> = get_random_permutation(&mut get_rng(seed), n);

    visit_by_key(
        &mut FixedRun {
            out: &mut out,
            dist: RangeDistribution::FullyRandom,
            data: &data,
            seed: Some(seed),
        },
        VisitKey::Fast,
    )?;

    Ok(())
}

/// The distributions of `sweep-n` and `fixed-input`, one run file each, since the plotting
/// scripts don't distinguish them.
const FILE_DISTRIBUTIONS: [(&str, RangeDistribution); 3] = [
    ("small", RangeDistribution::Small),
    ("random", RangeDistribution::FullyRandom),
    ("loguniform", RangeDistribution::LogUniform),
];

/// Creates one run file per entry of [`FILE_DISTRIBUTIONS`], in the same order.
fn create_distribution_files(run: &str) -> io::Result<Vec<BufWriter<File>>> {
    FILE_DISTRIBUTIONS
        .iter()
        .map(|(dist_name, _)| create_run_file(&format!("{run}_{dist_name}")))
        .collect()
}

fn run_main(
    run: &str,
    min_n: usize,
    max_n: usize,
    seeds: &[u64],
    visit: VisitKey,
) -> std::io::Result<()> {
    let mut outs = create_distribution_files(run)?;
    for &seed in seeds {
        eprintln!("data seed {seed}");
        for (out, (_, dist)) in outs.iter_mut().zip(FILE_DISTRIBUTIONS) {
            visit_by_key(
                &mut SizeSweep {
                    out,
                    dist,
                    min_n,
                    max_n,
                    seed,
                },
                visit,
            )?;
        }
    }

    Ok(())
}

/// `BenchmarkResult` without build time, which doesn't depend on the range size.
#[derive(Debug, Serialize)]
struct RangesResult {
    name: &'static str,
    params: BTreeMap<&'static str, usize>,
    distribution: String,
    n: usize,
    memory_bytes: usize,
    query_time: DistStatistics,
    query_latency: DistStatistics,
}

fn run_ranges(run: &str, args: &InputArgs) -> io::Result<()> {
    let input = args.input()?; // before creating the run file, so a bad input leaves none
    let mut out = create_run_file(&format!("{run}_ranges"))?;
    for_each_input(&input, args.seeds.get(), |seed, data| {
        visit_by_key(
            &mut RangesRun {
                out: &mut out,
                data,
                seed,
            },
            args.visit,
        )
    })
}

fn run_ranges_once<Family: RMQFamily<u32>>(
    out: &mut impl Write,
    data: &[u32],
    seed: Option<u64>,
) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    prefer_performance_cores();

    let n = data.len();
    // Built once and shared by every range size, since building doesn't depend on the ranges
    let rmq = <Family as RMQFamily<u32>>::Rmq::new(data);
    let memory_bytes = rmq.mem_size(SizeFlags::default());

    let b_max = (n - 1).ilog2() + 1;
    for b in 1..=b_max {
        let dist = RangeDistribution::PowerOfTwo(b);
        let (query_time, query_latency, _) = time_queries(&rmq, dist, n);
        let res = RangesResult {
            name: <Family as RMQFamily<u32>>::NAME,
            params: <Family as RMQFamily<u32>>::PARAMS.iter().copied().collect(),
            distribution: dist.name(),
            n,
            memory_bytes,
            query_time,
            query_latency,
        };
        write_result(out, seed, &res)?;
    }

    Ok(())
}

fn run_ranges_interleaved(run: &str, args: &InputArgs) -> io::Result<()> {
    let input = args.input()?; // before creating the run file, so a bad input leaves none
    let mut out = create_run_file(&format!("{run}_ranges_interleaved"))?;
    for_each_input(&input, args.seeds.get(), |seed, data| {
        visit_by_key(
            &mut RangesInterleavedRun {
                out: &mut out,
                data,
                seed,
            },
            args.visit,
        )
    })
}

fn run_ranges_interleaved_once<Family: RMQFamily<u32>>(
    out: &mut impl Write,
    data: &[u32],
    seed: Option<u64>,
) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    prefer_performance_cores();

    let n = data.len();
    let rmq = <Family as RMQFamily<u32>>::Rmq::new(data);
    let memory_bytes = rmq.mem_size(SizeFlags::default());

    let b_max = (n - 1).ilog2() + 1;
    let dists: Vec<RangeDistribution> = (1..=b_max).map(RangeDistribution::PowerOfTwo).collect();
    let results = time_queries_interleaved(&rmq, &dists, n);
    for (dist, (query_time, query_latency)) in dists.into_iter().zip(results) {
        let res = RangesResult {
            name: <Family as RMQFamily<u32>>::NAME,
            params: <Family as RMQFamily<u32>>::PARAMS.iter().copied().collect(),
            distribution: dist.name(),
            n,
            memory_bytes,
            query_time,
            query_latency,
        };
        write_result(out, seed, &res)?;
    }

    Ok(())
}

fn run_fixed_input(run: &str, args: &InputArgs) -> io::Result<()> {
    let input = args.input()?; // before creating the run file, so a bad input leaves none
    let mut outs = create_distribution_files(run)?;
    // Seeds outermost, so each seed's data is built once for all distributions
    for_each_input(&input, args.seeds.get(), |seed, data| {
        for (out, (_, dist)) in outs.iter_mut().zip(FILE_DISTRIBUTIONS) {
            visit_by_key(
                &mut FixedRun {
                    out,
                    dist,
                    data,
                    seed,
                },
                args.visit,
            )?;
        }
        Ok(())
    })
}
