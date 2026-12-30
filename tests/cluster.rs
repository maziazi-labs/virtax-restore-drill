//! Contract checks for `src/cluster.rs` (`Witness::blocks` and `Source::crash`).

use drill::cluster::{Source, Trouble, Witness};

struct StubSource {
    crashes: usize,
    fail_crash: bool,
}

impl Source for StubSource {
    async fn write(&mut self, _value: u64) -> Result<(), Trouble> {
        Ok(())
    }

    async fn capture(&mut self) -> Result<String, Trouble> {
        Ok("pt_0".into())
    }

    async fn plug(&mut self) -> Result<(), Trouble> {
        Ok(())
    }

    async fn unplug(&mut self) -> Result<(), Trouble> {
        Ok(())
    }

    async fn hibernate(&mut self) -> Result<bool, Trouble> {
        Ok(false)
    }

    async fn pause(&mut self) -> Result<(), Trouble> {
        Ok(())
    }

    async fn crash(&mut self) -> Result<(), Trouble> {
        if self.fail_crash {
            return Err(Trouble::Unclear("storage unavailable".into()));
        }
        self.crashes += 1;
        Ok(())
    }

    async fn read(&mut self) -> Result<Witness, Trouble> {
        Ok(Witness {
            memory: vec![1, 2, 3, 4],
            disk: vec![0],
            blocks: vec![1, 2, 4],
        })
    }
}

async fn run_crash(source: &mut impl Source) -> Result<(), Trouble> {
    source.crash().await
}

#[test]
fn witness_default_has_empty_blocks() {
    let witness = Witness::default();
    assert!(witness.memory.is_empty());
    assert!(witness.disk.is_empty());
    assert!(witness.blocks.is_empty());
}

#[test]
fn witness_holds_fault_mode_blocks_distinct_from_disk() {
    let witness = Witness {
        memory: vec![1, 2, 3, 4],
        disk: vec![0],
        blocks: vec![1, 2, 4],
    };
    assert_eq!(witness.memory, vec![1, 2, 3, 4]);
    assert_eq!(witness.disk, vec![0]);
    assert_eq!(witness.blocks, vec![1, 2, 4]);
}

#[test]
fn source_crash_is_callable_through_the_trait() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("current-thread runtime");

    runtime.block_on(async {
        let mut ok_source = StubSource {
            crashes: 0,
            fail_crash: false,
        };
        assert!(run_crash(&mut ok_source).await.is_ok());
        assert_eq!(ok_source.crashes, 1);

        let witness = ok_source.read().await.expect("read witness");
        assert_eq!(witness.blocks, vec![1, 2, 4]);

        let mut failing_source = StubSource {
            crashes: 0,
            fail_crash: true,
        };
        let err = run_crash(&mut failing_source)
            .await
            .expect_err("crash error");
        assert!(matches!(err, Trouble::Unclear(_)));
    });
}
