//! The operations, the random generator and the lists of sequences that the sweep and the shrinker use.
//! `docs/HANDOFF.md` says how they must behave.

use std::fmt;
use std::str::FromStr;

/// One operation of a sequence. Its name is lowercase kebab on the command line and in JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Op {
    Write,
    Capture,
    Plug,
    Unplug,
    Hibernate,
    Pause,
    /// Kills `virtax-storage`. Only `replay --faults` has it; `all` and `generate` never use it.
    Crash,
}

impl Op {
    /// The five operations that are possible in the current disk state.
    const fn choices(plugged: bool) -> [Op; 5] {
        if plugged {
            [
                Self::Write,
                Self::Capture,
                Self::Unplug,
                Self::Hibernate,
                Self::Pause,
            ]
        } else {
            [
                Self::Write,
                Self::Capture,
                Self::Plug,
                Self::Hibernate,
                Self::Pause,
            ]
        }
    }

    /// The name of the operation on the command line and in JSON.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Write => "write",
            Self::Capture => "capture",
            Self::Plug => "plug",
            Self::Unplug => "unplug",
            Self::Hibernate => "hibernate",
            Self::Pause => "pause",
            Self::Crash => "crash",
        }
    }
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Op {
    type Err = anyhow::Error;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        match name {
            "write" => Ok(Self::Write),
            "capture" => Ok(Self::Capture),
            "plug" => Ok(Self::Plug),
            "unplug" => Ok(Self::Unplug),
            "hibernate" => Ok(Self::Hibernate),
            "pause" => Ok(Self::Pause),
            "crash" => Ok(Self::Crash),
            _ => anyhow::bail!("unknown operation: {name}"),
        }
    }
}

/// `mulberry32`.
#[derive(Debug, Clone)]
pub struct Rng(u32);

impl Rng {
    /// Starts the generator from a seed.
    pub const fn new(seed: u32) -> Self {
        Self(seed)
    }

    /// The next number in `[0, 1)`.
    pub fn next_f64(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b79f5);
        let mut t = (self.0 ^ (self.0 >> 15)).wrapping_mul(1 | self.0);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t));
        f64::from(t ^ (t >> 14)) / 4294967296.0
    }
}

/// A sequence is valid when it is not empty and `plug` comes only while the disk is detached,
/// `unplug` only while it is attached.
pub fn valid(sequence: &[Op]) -> bool {
    let mut plugged = false;
    for &op in sequence {
        match op {
            Op::Plug if plugged => return false,
            Op::Unplug if !plugged => return false,
            Op::Plug => plugged = true,
            Op::Unplug => plugged = false,
            _ => {}
        }
    }
    !sequence.is_empty()
}

/// Every valid sequence of length `length`, before shuffling.
fn of_length(length: usize) -> Vec<Vec<Op>> {
    fn walk(prefix: &mut Vec<Op>, plugged: bool, length: usize, out: &mut Vec<Vec<Op>>) {
        if prefix.len() == length {
            out.push(prefix.clone());
            return;
        }
        for op in Op::choices(plugged) {
            let next = match op {
                Op::Plug => true,
                Op::Unplug => false,
                _ => plugged,
            };
            prefix.push(op);
            walk(prefix, next, length, out);
            prefix.pop();
        }
    }
    let mut out = Vec::new();
    walk(&mut Vec::with_capacity(length), false, length, &mut out);
    out
}

/// Every valid sequence of one to `up_to` operations, shortest first, shuffled within each length
/// by Fisher-Yates with seed 1.
pub fn all(up_to: usize) -> Vec<Vec<Op>> {
    let mut sequences = Vec::new();
    for length in 1..=up_to {
        let mut group = of_length(length);
        let mut random = Rng::new(1);
        for i in (1..group.len()).rev() {
            let j = (random.next_f64() * (i + 1) as f64) as usize;
            group.swap(i, j);
        }
        sequences.extend(group);
    }
    sequences
}

/// The `k`-th of `n` shards, with `k` from 1 to `n`: every sequence whose index `i % n == k - 1`.
pub fn shard(sequences: Vec<Vec<Op>>, k: usize, n: usize) -> Vec<Vec<Op>> {
    if n == 0 || k == 0 || k > n {
        return Vec::new();
    }
    sequences
        .into_iter()
        .enumerate()
        .filter(|(i, _)| i % n == k - 1)
        .map(|(_, sequence)| sequence)
        .collect()
}

/// Random operations of `length` that always have a `capture`.
/// Requires `length >= 1`: an empty sequence can never contain a `capture`.
pub fn generate(random: &mut Rng, length: usize) -> Vec<Op> {
    debug_assert!(length > 0, "generate needs length >= 1");
    loop {
        let mut sequence = Vec::with_capacity(length);
        let mut plugged = false;
        while sequence.len() < length {
            let op = Op::choices(plugged)[(random.next_f64() * 5.0) as usize];
            match op {
                Op::Plug => plugged = true,
                Op::Unplug => plugged = false,
                _ => {}
            }
            sequence.push(op);
        }
        if sequence.contains(&Op::Capture) {
            return sequence;
        }
    }
}

/// Every valid sequence one step shorter: without one operation, or without one `plug` and its `unplug`.
pub fn shorter(sequence: &[Op]) -> Vec<Vec<Op>> {
    let mut out = Vec::new();
    let mut add = |candidate: Vec<Op>| {
        if valid(&candidate) && !out.contains(&candidate) {
            out.push(candidate);
        }
    };

    for at in 0..sequence.len() {
        let mut candidate = sequence.to_vec();
        candidate.remove(at);
        add(candidate);
    }

    for plug_at in 0..sequence.len() {
        if sequence[plug_at] != Op::Plug {
            continue;
        }
        let Some(rest) = sequence[plug_at + 1..]
            .iter()
            .position(|&op| op == Op::Unplug)
        else {
            continue;
        };
        let unplug_at = plug_at + 1 + rest;
        add(sequence
            .iter()
            .enumerate()
            .filter(|(at, _)| *at != plug_at && *at != unplug_at)
            .map(|(_, &op)| op)
            .collect());
    }
    out
}
