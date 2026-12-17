use tdigest_cli::cli::{run, CliError};
use tdigest_cli::codec::{decode, encode, CodecError};
use tdigest_cli::tdigest::TDigest;

/// Tiny deterministic PRNG (xorshift64*) so tests need no dependencies.
struct Rng(u64);
impl Rng {
    fn next_f64(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545F4914F6CDD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn exact(sorted: &[f64], q: f64) -> f64 {
    sorted[((q * (sorted.len() - 1) as f64).round()) as usize]
}

fn rank_error(sorted: &[f64], est: f64, q: f64) -> f64 {
    let r = sorted.partition_point(|&v| v <= est) as f64 / sorted.len() as f64;
    (r - q).abs()
}

#[test]
fn uniform_quantiles_are_accurate() {
    let mut rng = Rng(42);
    let mut d = TDigest::new(100.0);
    let mut data: Vec<f64> = (0..100_000).map(|_| rng.next_f64()).collect();
    data.iter().for_each(|&x| {
        d.add(x);
    });
    data.sort_by(f64::total_cmp);
    for q in [0.001, 0.01, 0.1, 0.5, 0.9, 0.99, 0.999] {
        let est = d.quantile(q).unwrap();
        let err = rank_error(&data, est, q);
        assert!(err < 0.005, "q={q} est={est} exact={} err={err}", exact(&data, q));
    }
}

#[test]
fn tails_beat_middle_on_heavy_tail() {
    let mut rng = Rng(7);
    let mut d = TDigest::new(200.0);
    let mut data: Vec<f64> = (0..50_000).map(|_| -(1.0 - rng.next_f64()).ln()).collect();
    data.iter().for_each(|&x| {
        d.add(x);
    });
    data.sort_by(f64::total_cmp);
    let est = d.quantile(0.999).unwrap();
    assert!(rank_error(&data, est, 0.999) < 0.0005);
}

#[test]
fn cdf_inverts_quantile() {
    let mut d = TDigest::new(100.0);
    for i in 0..20_000 {
        d.add(i as f64);
    }
    for q in [0.05, 0.3, 0.5, 0.8, 0.97] {
        let x = d.quantile(q).unwrap();
        assert!((d.cdf(x).unwrap() - q).abs() < 0.01);
    }
    assert_eq!(d.cdf(-1.0), Some(0.0));
    assert_eq!(d.cdf(1e9), Some(1.0));
}

#[test]
fn merge_matches_single_digest() {
    let mut rng = Rng(99);
    let mut parts: Vec<TDigest> = (0..8).map(|_| TDigest::new(100.0)).collect();
    let mut whole = TDigest::new(100.0);
    let mut data = Vec::new();
    for i in 0..80_000 {
        let x = rng.next_f64() * rng.next_f64() * 100.0;
        parts[i % 8].add(x);
        whole.add(x);
        data.push(x);
    }
    let mut merged = TDigest::new(100.0);
    parts.iter().for_each(|p| merged.merge(p));
    data.sort_by(f64::total_cmp);
    assert_eq!(merged.count(), 80_000.0);
    for q in [0.01, 0.25, 0.5, 0.75, 0.99] {
        assert!(rank_error(&data, merged.quantile(q).unwrap(), q) < 0.01);
    }
    assert_eq!(merged.min(), whole.min());
    assert_eq!(merged.max(), whole.max());
}

#[test]
fn codec_round_trip() {
    let mut d = TDigest::new(80.0);
    for i in 0..10_000 {
        d.add((i % 977) as f64);
    }
    let bytes = encode(&mut d);
    let mut back = decode(&bytes).unwrap();
    assert_eq!(back.count(), d.count());
    assert_eq!(back.quantile(0.5), d.quantile(0.5));
    assert_eq!(back.max(), d.max());
}

#[test]
fn codec_rejects_garbage() {
    assert_eq!(decode(b"nope").unwrap_err(), CodecError::BadMagic);
    let mut d = TDigest::new(50.0);
    d.add(1.0);
    d.add(2.0);
    let bytes = encode(&mut d);
    assert_eq!(decode(&bytes[..bytes.len() - 3]).unwrap_err(), CodecError::Truncated);
    let mut extra = bytes.clone();
    extra.push(0);
    assert_eq!(decode(&extra).unwrap_err(), CodecError::TrailingBytes);
    let mut bad = bytes.clone();
    let off = bytes.len() - 8; // last weight -> negative
    bad[off..].copy_from_slice(&(-1.0f64).to_le_bytes());
    assert!(matches!(decode(&bad), Err(CodecError::Invalid(_))));
}

fn cli(args: &[&str], input: &str) -> Result<String, CliError> {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let mut out = Vec::new();
    run(&args, &mut input.as_bytes(), &mut out)?;
    Ok(String::from_utf8(out).unwrap())
}

#[test]
fn cli_summary_reports_and_skips_junk() {
    let input: String = (1..=100).map(|i| format!("{i}\n")).collect::<String>() + "oops NaN\n";
    let out = cli(&["summary", "--bins", "4"], &input).unwrap();
    assert!(out.contains("count  100"));
    assert!(out.contains("skipped 2"));
    assert!(out.contains("max    100"));
    assert!(out.contains('█'));
}

#[test]
fn cli_errors() {
    assert!(matches!(cli(&["summary"], "abc"), Err(CliError::NoData)));
    assert!(matches!(cli(&["bogus"], ""), Err(CliError::Usage(_))));
    assert!(matches!(cli(&["build"], "1"), Err(CliError::Usage(_))));
    assert!(matches!(cli(&["query", "/nonexistent/x.td"], ""), Err(CliError::Io(_))));
}

#[test]
fn cli_build_merge_query_flow() {
    let dir = std::env::temp_dir().join(format!("tdigest-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b, m) = (dir.join("a.td"), dir.join("b.td"), dir.join("m.td"));
    let lo: String = (1..=500).map(|i| format!("{i} ")).collect();
    let hi: String = (501..=1000).map(|i| format!("{i} ")).collect();
    cli(&["build", "-o", a.to_str().unwrap()], &lo).unwrap();
    cli(&["build", "-o", b.to_str().unwrap()], &hi).unwrap();
    let msg = cli(&["merge", "-o", m.to_str().unwrap(), a.to_str().unwrap(), b.to_str().unwrap()], "").unwrap();
    assert!(msg.contains("1000 values"));
    let out = cli(&["query", m.to_str().unwrap(), "-q", "0.5", "-x", "250"], "").unwrap();
    assert!(out.contains("q0.5 = 50"), "{out}");
    assert!(out.contains("cdf(250) = 0.2"), "{out}");
    std::fs::write(&a, b"junk").unwrap();
    assert!(matches!(cli(&["query", a.to_str().unwrap()], ""), Err(CliError::Codec(..))));
    std::fs::remove_dir_all(dir).ok();
}
