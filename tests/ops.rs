//! The sweep's list of sequences and the generator, against `docs/HANDOFF.md`.

use drill::ops::{Op, Rng, all, generate, shard, shorter, valid};
use std::collections::HashSet;

fn names(sequence: &[Op]) -> String {
    sequence
        .iter()
        .map(|op| op.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse(sequence: &str) -> Vec<Op> {
    sequence
        .split_whitespace()
        .map(|name| name.parse::<Op>().expect("known op"))
        .collect()
}

#[test]
fn an_empty_sequence_is_not_valid() {
    assert!(!valid(&[]));
    assert!(valid(&[Op::Capture]));
}

#[test]
fn valid_only_allows_plug_while_detached_and_unplug_while_attached() {
    assert!(valid(&[Op::Plug, Op::Write, Op::Unplug, Op::Capture]));
    assert!(valid(&[Op::Plug]));
    assert!(!valid(&[Op::Unplug]));
    assert!(!valid(&[Op::Plug, Op::Plug, Op::Unplug]));
    assert!(!valid(&[Op::Plug, Op::Unplug, Op::Unplug]));
    assert!(!valid(&[Op::Capture, Op::Unplug, Op::Plug]));
}

#[test]
fn all_four_has_every_valid_sequence_once_and_shortest_first() {
    let sequences = all(4);
    assert_eq!(sequences.len(), 780);
    assert_eq!(sequences.iter().collect::<HashSet<_>>().len(), 780);
    assert!(sequences.iter().all(|sequence| valid(sequence)));
    assert_eq!(
        sequences
            .iter()
            .filter(|sequence| !sequence.contains(&Op::Plug))
            .count(),
        340
    );
    assert_eq!(
        sequences
            .iter()
            .filter(|sequence| sequence.contains(&Op::Capture))
            .count(),
        780 - (4 + 16 + 64 + 256)
    );
    assert_eq!(
        sequences.iter().map(Vec::len).collect::<Vec<_>>(),
        (1..=4)
            .flat_map(|len| vec![len; 5usize.pow(len as u32)])
            .collect::<Vec<_>>()
    );
    assert!(all(0).is_empty());
    assert_eq!(all(1).len(), 5);
    assert_eq!(all(3), &sequences[..155]);
}

#[test]
fn ten_shards_together_equal_all_four_and_end_in_all_six_operations() {
    let sequences = all(4);
    let mut together = Vec::new();
    for k in 1..=10 {
        let part = shard(sequences.clone(), k, 10);
        assert_eq!(part.len(), 78);
        let ends = part
            .iter()
            .map(|sequence| *sequence.last().expect("non-empty sequence"))
            .collect::<HashSet<_>>();
        assert_eq!(ends.len(), 6, "shard {k} ended in {ends:?}");
        for (i, sequence) in part.iter().enumerate() {
            assert_eq!(sequence, &sequences[i * 10 + k - 1]);
        }
        together.extend(part);
    }
    assert_eq!(
        together.iter().collect::<HashSet<_>>(),
        sequences.iter().collect::<HashSet<_>>()
    );
    assert_eq!(together.len(), 780);
    assert!(shard(sequences.clone(), 0, 10).is_empty());
    assert!(shard(sequences, 11, 10).is_empty());
    assert!(shard(vec![vec![Op::Capture]], 1, 0).is_empty());
}

#[test]
fn rng_gives_the_fixed_numbers() {
    let mut random = Rng::new(1);
    let numbers: Vec<f64> = (0..10).map(|_| random.next_f64()).collect();
    assert_eq!(
        numbers,
        [
            0.6270739405881613,
            0.002735721180215478,
            0.5274470399599522,
            0.9810509674716741,
            0.9683778982143849,
            0.281103502959013,
            0.6128388606011868,
            0.7207431411370635,
            0.425796952098608,
            0.9948229456786066,
        ]
    );
}

// Fixed expected output of `generate(random, 8)` for seeds 1 to 4.
const EXPECTED: [(u32, &[&str]); 4] = [
    (
        1,
        &[
            "hibernate write plug pause pause capture hibernate hibernate",
            "plug pause unplug plug write unplug capture write",
            "plug write capture hibernate capture write write unplug",
            "plug hibernate capture capture hibernate unplug hibernate write",
            "hibernate plug hibernate pause capture hibernate write capture",
            "plug capture write hibernate unplug write capture write",
            "hibernate pause capture pause hibernate plug capture hibernate",
            "pause capture pause plug pause hibernate write hibernate",
            "pause write pause write capture write plug capture",
            "hibernate plug unplug write pause pause capture write",
            "capture pause capture write hibernate plug capture write",
            "write write capture hibernate hibernate write plug unplug",
            "capture hibernate capture pause pause pause write write",
            "write pause capture hibernate pause write capture pause",
            "hibernate hibernate capture write write plug unplug capture",
            "pause capture pause pause hibernate hibernate capture capture",
            "capture capture capture pause pause write capture write",
            "write hibernate capture capture write pause capture pause",
            "plug unplug hibernate capture capture plug hibernate hibernate",
            "write capture hibernate hibernate write capture plug pause",
        ],
    ),
    (
        2,
        &[
            "hibernate capture capture plug pause hibernate unplug capture",
            "hibernate write hibernate capture plug pause unplug write",
            "hibernate capture pause write pause write write write",
            "write pause plug hibernate pause capture unplug capture",
            "plug write pause pause unplug capture pause pause",
            "plug capture write pause capture unplug hibernate pause",
            "pause plug capture hibernate hibernate hibernate pause capture",
            "capture capture plug write capture pause write hibernate",
            "capture plug capture pause unplug pause capture write",
            "hibernate write hibernate hibernate hibernate capture capture hibernate",
            "pause plug capture unplug plug unplug plug capture",
            "capture pause plug unplug capture write capture pause",
            "write pause capture pause capture capture hibernate pause",
            "capture plug pause pause capture unplug pause pause",
            "plug pause write capture capture write capture pause",
            "capture capture pause write capture write hibernate hibernate",
            "plug hibernate capture pause write hibernate hibernate pause",
            "write plug write capture capture pause unplug hibernate",
            "write hibernate write pause write capture write pause",
            "write hibernate plug unplug write capture plug pause",
        ],
    ),
    (
        3,
        &[
            "capture plug write write hibernate unplug hibernate pause",
            "capture hibernate capture hibernate plug pause unplug write",
            "pause capture pause hibernate plug hibernate write capture",
            "plug unplug write capture plug pause unplug plug",
            "plug unplug hibernate pause hibernate capture hibernate hibernate",
            "write plug pause capture unplug capture plug unplug",
            "plug capture hibernate write pause hibernate hibernate hibernate",
            "pause plug pause pause pause capture hibernate pause",
            "capture plug write hibernate unplug capture pause write",
            "pause write plug pause write hibernate write capture",
            "hibernate capture pause write pause write capture plug",
            "plug unplug capture hibernate write plug hibernate capture",
            "plug capture pause write write write write pause",
            "hibernate pause capture write capture capture write write",
            "plug capture write unplug plug capture pause pause",
            "pause capture capture capture capture hibernate write write",
            "capture pause capture plug write unplug pause write",
            "pause capture write write plug hibernate pause unplug",
            "plug pause hibernate pause pause hibernate capture unplug",
            "pause plug write write unplug capture hibernate pause",
        ],
    ),
    (
        4,
        &[
            "pause capture capture write capture plug write pause",
            "hibernate hibernate hibernate capture hibernate pause plug hibernate",
            "plug unplug hibernate pause pause plug capture hibernate",
            "capture hibernate plug capture unplug write plug unplug",
            "hibernate write pause plug capture unplug write hibernate",
            "capture plug write pause pause pause capture write",
            "hibernate plug pause capture hibernate capture unplug hibernate",
            "write capture plug hibernate pause write unplug hibernate",
            "pause hibernate capture hibernate hibernate capture pause hibernate",
            "write pause capture pause pause plug write write",
            "write write hibernate write pause pause hibernate capture",
            "capture hibernate pause capture hibernate hibernate hibernate pause",
            "pause hibernate write hibernate pause write capture hibernate",
            "capture pause pause write hibernate plug pause unplug",
            "capture capture pause pause capture write hibernate write",
            "pause capture plug hibernate write pause unplug pause",
            "hibernate hibernate pause capture plug unplug plug unplug",
            "capture plug unplug hibernate hibernate write hibernate pause",
            "plug write capture hibernate capture capture unplug pause",
            "plug hibernate unplug pause write capture pause write",
        ],
    ),
];

#[test]
fn generate_gives_the_expected_sequences_for_seeds_one_to_four() {
    for (seed, expected) in EXPECTED {
        let mut random = Rng::new(seed);
        for want in expected {
            let got = generate(&mut random, 8);
            assert_eq!(names(&got), *want, "seed {seed}");
            assert!(valid(&got));
            assert!(got.contains(&Op::Capture));
        }
    }
}

#[test]
fn shorter_leaves_out_one_operation_or_one_plug_unplug_pair() {
    let sequence = parse("capture plug write unplug hibernate");
    let got = shorter(&sequence);
    let expected = [
        "plug write unplug hibernate",
        "capture plug unplug hibernate",
        "capture plug write hibernate",
        "capture plug write unplug",
        "capture write hibernate",
    ];
    assert_eq!(
        got.iter()
            .map(|candidate| names(candidate))
            .collect::<Vec<_>>(),
        expected
    );
    assert!(shorter(&[Op::Capture]).is_empty());
    assert!(shorter(&[]).is_empty());
}

#[test]
fn shorter_never_answers_an_empty_invalid_or_repeated_sequence() {
    for sequence in all(3) {
        let got = shorter(&sequence);
        let mut unique = HashSet::new();
        for candidate in &got {
            let drop = sequence.len() - candidate.len();
            assert!(
                drop == 1 || drop == 2,
                "dropped {drop} operations from {}",
                names(&sequence)
            );
            assert!(valid(candidate));
            assert_ne!(candidate, &sequence);
            assert!(
                unique.insert(candidate),
                "repeated candidate for {}",
                names(&sequence)
            );
        }
    }
}

#[test]
fn operations_round_trip_their_names() {
    for op in [
        Op::Write,
        Op::Capture,
        Op::Plug,
        Op::Unplug,
        Op::Hibernate,
        Op::Pause,
    ] {
        assert_eq!(op.as_str().parse::<Op>().expect("known op"), op);
        assert_eq!(op.to_string(), op.as_str());
    }
    assert!("hnut".parse::<Op>().is_err());
}

#[test]
#[should_panic(expected = "generate needs length >= 1")]
fn generate_requires_a_positive_length() {
    generate(&mut Rng::new(1), 0);
}
