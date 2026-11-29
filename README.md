# utf8-bench

Benchmarks the standard library's `str::from_utf8` and `String::from_utf8_lossy`
on 24 MiB of real text in `corpus/`, and writes the raw timings as CSV to
stdout. It measures the toolchain it is built with:

    cargo +nightly run --release -- > nightly.csv

Options: `--rounds N` (default 10), `--seed N` (default 1), `--corpus DIR`, and
the benchmarks to run, any of `valid errors lossy0 lossy1 lossy10 lossy50`
(default: all). Runs with the same seed and benchmarks see the same inputs.

## Benchmarks

For every benchmark, file and k from 0 to 20, each round takes 2^20 / 2^k
random slices of the file and times one pass over them. The slices are 1 to
2^k - 1 bytes long and start and end on a codepoint boundary (for k = 0 they
are empty). The batches run in a random order.

- `valid`: `str::from_utf8` on the slices.
- `errors`: `str::from_utf8` with one byte of each slice set to 0xFF.
- `lossyP`: `String::from_utf8_lossy` with about P% of the bytes set to 0xFF.

The output has one CSV row per batch: `round,bench,source,k,calls,bytes,ns`,
where `calls` is the number of slices, `bytes` their total length and `ns` the
time for the whole batch.

## Corpus

All files are valid UTF-8, about 1 MiB each.

- `prose/<lang>.txt`: Wikipedia article text in 20 languages, from Wikimedia's
  CirrusSearch dumps (November 2026), with parenthesized text removed.
- `code/std.rs`: the Rust standard library's source code, concatenated.
- `code/wiki.html`: a few full English Wikipedia pages as served.
- `code/currencies.json`: the currency names from the Unicode CLDR 49 JSON
  release for the same 20 languages, concatenated.
- `social/tweets.txt`: tweets containing emoji, from the Hugging Face dataset
  `enryu43/twitter100m_tweets`.
