//! Command-line front end. `run` is generic over IO so it can be tested.

use crate::codec::{self, CodecError};
use crate::render;
use crate::tdigest::TDigest;
use std::fmt;
use std::io::{Read, Write};

#[derive(Debug)]
pub enum CliError {
    Usage(String),
    Io(String),
    Codec(String, CodecError),
    NoData,
}

impl CliError {
    pub fn exit_code(&self) -> i32 {
        match self {
            CliError::Usage(_) => 2,
            _ => 1,
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CliError::Usage(m) => write!(f, "{m}\n\n{USAGE}"),
            CliError::Io(m) => write!(f, "{m}"),
            CliError::Codec(p, e) => write!(f, "{p}: {e}"),
            CliError::NoData => write!(f, "no numeric input"),
        }
    }
}

impl std::error::Error for CliError {}

impl From<std::io::Error> for CliError {
    fn from(e: std::io::Error) -> Self {
        CliError::Io(e.to_string())
    }
}

pub const USAGE: &str = "\
usage:
  tdigest summary [-c COMPRESSION] [--bins N] [FILE...]   stats + histogram of numbers (stdin if no FILE)
  tdigest build -o OUT.td [-c COMPRESSION] [FILE...]      save a sketch
  tdigest merge -o OUT.td A.td B.td ...                   combine sketches
  tdigest query SKETCH.td [-q 0.5,0.99] [-x 10,20]        quantiles (-q) and CDF values (-x)

Input is whitespace-separated numbers; unparsable tokens are skipped and counted.";

pub fn run(args: &[String], stdin: &mut dyn Read, out: &mut dyn Write) -> Result<(), CliError> {
    let Some((cmd, rest)) = args.split_first() else {
        return Err(CliError::Usage("missing command".into()));
    };
    match cmd.as_str() {
        "summary" => summary(rest, stdin, out),
        "build" => build(rest, stdin, out),
        "merge" => merge(rest, out),
        "query" => query(rest, out),
        "-h" | "--help" | "help" => {
            writeln!(out, "{USAGE}")?;
            Ok(())
        }
        other => Err(CliError::Usage(format!("unknown command '{other}'"))),
    }
}

#[derive(Default)]
struct Opts {
    compression: Option<f64>,
    bins: Option<usize>,
    output: Option<String>,
    quantiles: Option<String>,
    xs: Option<String>,
    positional: Vec<String>,
}

fn parse_opts(args: &[String]) -> Result<Opts, CliError> {
    let mut o = Opts::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| {
            it.next().cloned().ok_or_else(|| CliError::Usage(format!("{name} needs a value")))
        };
        match a.as_str() {
            "-c" | "--compression" => {
                let v = val(a)?;
                o.compression = Some(v.parse().map_err(|_| CliError::Usage(format!("bad compression '{v}'")))?);
            }
            "--bins" => {
                let v = val(a)?;
                o.bins = Some(v.parse().map_err(|_| CliError::Usage(format!("bad bin count '{v}'")))?);
            }
            "-o" | "--output" => o.output = Some(val(a)?),
            "-q" => o.quantiles = Some(val(a)?),
            "-x" => o.xs = Some(val(a)?),
            s if s.starts_with('-') && s.len() > 1 => {
                return Err(CliError::Usage(format!("unknown option '{s}'")))
            }
            _ => o.positional.push(a.clone()),
        }
    }
    Ok(o)
}

/// Feed all tokens from the sources into a digest; returns (digest, skipped).
fn ingest(files: &[String], stdin: &mut dyn Read, compression: f64) -> Result<(TDigest, usize), CliError> {
    let mut d = TDigest::new(compression);
    let mut skipped = 0;
    let mut feed = |text: &str| {
        for tok in text.split_whitespace() {
            match tok.parse::<f64>() {
                Ok(x) if d.add(x) => {}
                _ => skipped += 1,
            }
        }
    };
    if files.is_empty() {
        let mut s = String::new();
        stdin.read_to_string(&mut s)?;
        feed(&s);
    } else {
        for f in files {
            let s = std::fs::read_to_string(f).map_err(|e| CliError::Io(format!("{f}: {e}")))?;
            feed(&s);
        }
    }
    if d.is_empty() {
        return Err(CliError::NoData);
    }
    Ok((d, skipped))
}

fn summary(args: &[String], stdin: &mut dyn Read, out: &mut dyn Write) -> Result<(), CliError> {
    let o = parse_opts(args)?;
    let (mut d, skipped) = ingest(&o.positional, stdin, o.compression.unwrap_or(100.0))?;
    write!(out, "{}", render::summary(&mut d))?;
    if skipped > 0 {
        writeln!(out, "skipped {skipped} unparsable token(s)")?;
    }
    writeln!(out)?;
    write!(out, "{}", render::histogram(&mut d, o.bins.unwrap_or(12), 40))?;
    Ok(())
}

fn build(args: &[String], stdin: &mut dyn Read, out: &mut dyn Write) -> Result<(), CliError> {
    let o = parse_opts(args)?;
    let path = o.output.clone().ok_or_else(|| CliError::Usage("build needs -o OUT".into()))?;
    let (mut d, skipped) = ingest(&o.positional, stdin, o.compression.unwrap_or(100.0))?;
    std::fs::write(&path, codec::encode(&mut d)).map_err(|e| CliError::Io(format!("{path}: {e}")))?;
    writeln!(out, "wrote {path}: {} values, {} centroids, {skipped} skipped", d.count(), d.centroids().len())?;
    Ok(())
}

fn load(path: &str) -> Result<TDigest, CliError> {
    let bytes = std::fs::read(path).map_err(|e| CliError::Io(format!("{path}: {e}")))?;
    codec::decode(&bytes).map_err(|e| CliError::Codec(path.to_string(), e))
}

fn merge(args: &[String], out: &mut dyn Write) -> Result<(), CliError> {
    let o = parse_opts(args)?;
    let path = o.output.clone().ok_or_else(|| CliError::Usage("merge needs -o OUT".into()))?;
    if o.positional.len() < 2 {
        return Err(CliError::Usage("merge needs at least two sketches".into()));
    }
    let mut acc = load(&o.positional[0])?;
    for p in &o.positional[1..] {
        acc.merge(&load(p)?);
    }
    std::fs::write(&path, codec::encode(&mut acc)).map_err(|e| CliError::Io(format!("{path}: {e}")))?;
    writeln!(out, "wrote {path}: {} values, {} centroids", acc.count(), acc.centroids().len())?;
    Ok(())
}

fn parse_list(s: &str, what: &str) -> Result<Vec<f64>, CliError> {
    s.split(',')
        .map(|t| t.trim().parse::<f64>().map_err(|_| CliError::Usage(format!("bad {what} '{t}'"))))
        .collect()
}

fn query(args: &[String], out: &mut dyn Write) -> Result<(), CliError> {
    let o = parse_opts(args)?;
    let [path] = o.positional.as_slice() else {
        return Err(CliError::Usage("query takes exactly one sketch file".into()));
    };
    let mut d = load(path)?;
    if d.is_empty() {
        return Err(CliError::NoData);
    }
    let qs = match &o.quantiles {
        Some(s) => parse_list(s, "quantile")?,
        None if o.xs.is_none() => vec![0.5, 0.9, 0.99],
        None => vec![],
    };
    for q in qs {
        if !(0.0..=1.0).contains(&q) {
            return Err(CliError::Usage(format!("quantile {q} outside [0, 1]")));
        }
        writeln!(out, "q{q} = {}", render::fmt_num(d.quantile(q).unwrap()))?;
    }
    if let Some(s) = &o.xs {
        for x in parse_list(s, "value")? {
            writeln!(out, "cdf({}) = {:.4}", render::fmt_num(x), d.cdf(x).unwrap())?;
        }
    }
    Ok(())
}
