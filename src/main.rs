//! Benchmarks the standard library's `str::from_utf8` and
//! `String::from_utf8_lossy` on the files in `corpus/`, writing the raw
//! timings as CSV to stdout. See README.md.

use rand::seq::SliceRandom;
use rand::{Rng, RngExt, SeedableRng};
use rand_pcg::Pcg64;
use std::hint::black_box;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

const USAGE: &str = "\
usage: utf8-bench [--rounds N] [--seed N] [--corpus DIR] [BENCH...]

BENCH is any of: valid errors lossy0 lossy1 lossy10 lossy50 (default: all)";

/// Size classes: a batch of class k holds slices of 1..2^k bytes (empty for k = 0).
const MAX_K: u32 = 20;

#[derive(Clone, Copy, PartialEq)]
enum Bench {
    /// `str::from_utf8` on valid input.
    Valid,
    /// `str::from_utf8` on input with one invalid byte per slice.
    Errors,
    /// `String::from_utf8_lossy` with about this percentage of bytes replaced by 0xFF.
    Lossy(u32),
}

const BENCHES: [Bench; 6] = [
    Bench::Valid,
    Bench::Errors,
    Bench::Lossy(0),
    Bench::Lossy(1),
    Bench::Lossy(10),
    Bench::Lossy(50),
];

impl Bench {
    fn name(self) -> String {
        match self {
            Bench::Valid => "valid".into(),
            Bench::Errors => "errors".into(),
            Bench::Lossy(p) => format!("lossy{p}"),
        }
    }
}

struct Source {
    /// The path below the corpus directory, `<group>/<file>`.
    name: String,
    data: String,
    /// The offsets of the codepoints in `data`.
    starts: Vec<u32>,
}

/// Reads every `DIR/<group>/<file>`, sorted by path.
fn load_sources(dir: &Path) -> Vec<Source> {
    let sorted = |dir: &Path| {
        let mut v: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|e| e.unwrap().path())
            .collect();
        v.sort();
        v
    };
    let mut sources = Vec::new();
    for group in sorted(dir).into_iter().filter(|p| p.is_dir()) {
        for file in sorted(&group).into_iter().filter(|p| p.is_file()) {
            let name = format!(
                "{}/{}",
                group.file_name().unwrap().to_string_lossy(),
                file.file_name().unwrap().to_string_lossy()
            );
            let data = String::from_utf8(std::fs::read(&file).unwrap())
                .unwrap_or_else(|_| panic!("{name} is not valid UTF-8"));
            let starts = data.char_indices().map(|(i, _)| i as u32).collect();
            sources.push(Source { name, data, starts });
        }
    }
    assert!(!sources.is_empty(), "no files in {}", dir.display());
    sources
}

/// `n` slices of `source` at random offsets: empty for k = 0, otherwise drawn
/// uniformly from the slices of 1..2^k bytes that start and end at codepoint
/// boundaries.
fn batch<'a>(source: &'a Source, rng: &mut Pcg64, k: u32, n: usize) -> Vec<&'a [u8]> {
    let data = &source.data;
    (0..n)
        .map(|_| {
            if k == 0 {
                let start = rng.random_range(0..=data.len());
                return &data.as_bytes()[start..start];
            }
            loop {
                let start = source.starts[rng.random_range(0..source.starts.len())] as usize;
                let end = start + rng.random_range(1..1 << k);
                if end <= data.len() && data.is_char_boundary(end) {
                    return &data.as_bytes()[start..end];
                }
            }
        })
        .collect()
}

/// The input of `bench` for one batch: a copy of `clean` with the bench's
/// corruption applied, as one buffer and the end of each slice in it.
fn corrupt(bench: Bench, clean: &[&[u8]], rng: &mut Pcg64) -> (Vec<u8>, Vec<usize>) {
    let mut buf = Vec::with_capacity(clean.iter().map(|s| s.len()).sum());
    let mut ends = Vec::with_capacity(clean.len());
    for s in clean {
        let start = buf.len();
        buf.extend_from_slice(s);
        if bench == Bench::Errors {
            buf[start + rng.random_range(0..s.len())] = 0xff;
        }
        ends.push(buf.len());
    }
    if let Bench::Lossy(p) = bench {
        // Each byte is replaced with probability threshold / 256, about p%.
        let threshold = ((p * 256 + 50) / 100) as u8;
        let mut noise = vec![0; buf.len()];
        rng.fill_bytes(&mut noise);
        for (b, &r) in buf.iter_mut().zip(&noise) {
            *b = if r < threshold { 0xff } else { *b };
        }
    }
    (buf, ends)
}

#[inline(never)]
fn validate(s: &[u8]) -> bool {
    black_box(std::str::from_utf8(s)).is_ok()
}

#[inline(never)]
fn lossy(s: &[u8]) -> usize {
    black_box(String::from_utf8_lossy(s)).len()
}

/// Reads one byte per cache line of `slices`, so that timing starts with the
/// batch in cache without running the function under test on it first.
fn warm(slices: &[&[u8]]) {
    let mut acc = 0u8;
    for s in slices {
        for i in (0..s.len()).step_by(64) {
            acc ^= s[i];
        }
    }
    black_box(acc);
}

/// Returns the nanoseconds `bench` takes for all of `slices`.
fn time(bench: Bench, slices: &[&[u8]]) -> u64 {
    let start = Instant::now();
    let mut acc = 0;
    for &s in slices {
        acc += match bench {
            Bench::Valid | Bench::Errors => validate(black_box(s)) as usize,
            Bench::Lossy(_) => lossy(black_box(s)),
        };
    }
    let ns = start.elapsed().as_nanos() as u64;
    match bench {
        Bench::Valid => assert_eq!(acc, slices.len(), "valid input was rejected"),
        Bench::Errors => assert_eq!(acc, 0, "invalid input was accepted"),
        Bench::Lossy(_) => {
            black_box(acc);
        }
    }
    ns
}

/// Times every (bench, source, k) cell once per round, in a random order, and
/// prints a CSV row for each.
fn run(benches: &[Bench], sources: &[Source], rounds: u64, seed: u64) {
    let mut cells: Vec<(usize, usize, u32)> = Vec::new();
    for (b, &bench) in benches.iter().enumerate() {
        let first_k = (bench == Bench::Errors) as u32;
        for s in 0..sources.len() {
            cells.extend((first_k..=MAX_K).map(|k| (b, s, k)));
        }
    }
    println!("round,bench,source,k,calls,bytes,ns");
    let mut rng = Pcg64::seed_from_u64(seed);
    let begin = Instant::now();
    for round in 0..rounds {
        cells.shuffle(&mut rng);
        let mut out = String::new();
        for &(b, s, k) in &cells {
            let bench = benches[b];
            let source = &sources[s];
            let clean = batch(source, &mut rng, k, (1 << 20) >> k);
            let (buf, ends) = corrupt(bench, &clean, &mut rng);
            let slices: Vec<&[u8]> = ends
                .iter()
                .scan(0, |start, &end| {
                    Some(&buf[std::mem::replace(start, end)..end])
                })
                .collect();
            warm(&slices);
            let ns = time(bench, &slices);
            out += &format!(
                "{round},{},{},{k},{},{},{ns}\n",
                bench.name(),
                source.name,
                slices.len(),
                buf.len()
            );
        }
        std::io::stdout().write_all(out.as_bytes()).unwrap();
        eprintln!(
            "round {}/{rounds} done after {:.0}s",
            round + 1,
            begin.elapsed().as_secs_f64()
        );
    }
}

fn main() {
    let (mut rounds, mut seed) = (10, 1);
    let mut corpus = concat!(env!("CARGO_MANIFEST_DIR"), "/corpus").to_owned();
    let mut benches = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| panic!("{USAGE}"));
        match arg.as_str() {
            "--rounds" => rounds = value().parse().expect(USAGE),
            "--seed" => seed = value().parse().expect(USAGE),
            "--corpus" => corpus = value(),
            name => benches.push(
                *BENCHES
                    .iter()
                    .find(|b| b.name() == name)
                    .unwrap_or_else(|| panic!("{USAGE}")),
            ),
        }
    }
    if benches.is_empty() {
        benches = BENCHES.to_vec();
    }
    run(&benches, &load_sources(corpus.as_ref()), rounds, seed);
}
