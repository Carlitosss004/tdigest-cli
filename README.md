# tdigest-cli

A dependency-free Rust implementation of the **merging t-digest** with a small CLI. It turns a stream of numbers into a sketch of about 1 KB. You can query that sketch for any quantile or CDF value, save it, and merge it with sketches from other machines or time windows.

Exact percentiles need every value in memory and a sort. A t-digest keeps a few dozen weighted centroids. The k1 (arcsin) scale function makes centroids near the tails tiny, so p99 and p99.9 stay accurate while the middle is compressed hard. Sketches are mergeable, so per-shard latency digests can be combined into one global percentile.

## Install and run

```
cargo build --release
target/release/tdigest summary latencies.txt      # or pipe via stdin
```

Commands:

```
tdigest summary [-c COMPRESSION] [--bins N] [FILE...]
tdigest build -o OUT.td [-c COMPRESSION] [FILE...]
tdigest merge -o OUT.td A.td B.td ...
tdigest query SKETCH.td [-q 0.5,0.99] [-x 10,20]
```

Input is whitespace-separated numbers. Unparsable tokens are skipped and counted.

## Example

200,000 exponential "latencies" (mean 50), summarised, then built twice and merged:

```
$ tdigest summary lat.txt
count  200000
min    0.001
p1     0.5093
p25    14.3717
p50    34.5976
p75    69.2646
p95    150.3496
p99    231.3928
max    547.591

       0.001 .. 45.6335         119855 ████████████████████████████████████████
     45.6335 .. 91.266           47689 ████████████████
      91.266 .. 136.8985         19442 ██████
    ...
$ tdigest build -o a.td lat.txt && tdigest build -o b.td lat.txt
wrote a.td: 200000 values, 58 centroids, 0 skipped
$ tdigest merge -o m.td a.td b.td
wrote m.td: 400000 values, 56 centroids
$ tdigest query m.td -q 0.5,0.999 -x 100
q0.5 = 34.5976
q0.999 = 353.5943
cdf(100) = 0.8638
```

The exact values from `sort` are p50 = 34.519 and p99.9 = 347.965. The 400,000-value sketch file is 928 bytes.

## Tests

```
cargo test
```

The tests check accuracy in rank-error terms against exact sorted data (uniform and heavy-tailed), CDF/quantile consistency, merge versus single-pass results, codec round trips and corruption rejection, and the CLI flow end to end.

## Design

- `tdigest.rs`: buffer, sort, then greedy merge under the k1 size limit. `quantile` and `cdf` interpolate between centroid centres, anchored by the exact min and max.
- `codec.rs`: a small binary format (`TDG1`, little endian) that validates length, finiteness, positive weights and ordering on decode.
- `render.rs`: summary table and a histogram derived from CDF differences.
- `cli.rs`: argument parsing and commands, generic over `Read`/`Write` so it is testable without a process.


---
<sub>Part of my daily project series, built autonomously with Ponos and Claude Code.</sub>
