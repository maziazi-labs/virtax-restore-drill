//! The shared contract of `src/cluster.rs`: `Witness::blocks` and `Source::crash`, per "Fault mode" of
//! `docs/HANDOFF.md`.

use drill::cluster::{Cluster, Source, Trouble, Witness};
use made_up::{MadeUp, Step, block_on};

#[allow(dead_code)]
mod made_up;

#[test]
fn witness_blocks_start_empty_and_hold_the_numbers_that_were_read() {
    let empty = Witness::default();
    assert_eq!(empty.blocks, Vec::<u64>::new());
    let witness = Witness {
        memory: vec![0],
        disk: vec![0],
        blocks: vec![1, 2, 3],
    };
    assert_eq!(witness.blocks, [1, 2, 3]);
}

#[test]
fn crash_is_a_call_of_a_source() {
    let cluster = MadeUp::new();
    let mut source = block_on(Cluster::start(&cluster)).expect("start");
    block_on(source.crash()).expect("crash");
    assert_eq!(cluster.step_calls(), 1);
}

#[test]
fn a_crash_that_finds_the_source_gone_answers_lost() {
    let cluster = MadeUp::new().step(0, Step::Lost("the source machine is gone".into()));
    let mut source = block_on(Cluster::start(&cluster)).expect("start");
    match block_on(source.crash()) {
        Err(Trouble::Lost(reason)) => assert_eq!(reason, "the source machine is gone"),
        other => panic!("expected Lost, got {other:?}"),
    }
}
