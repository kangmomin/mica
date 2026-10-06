use mica_storage::btree::{Btree, KeyField, KeySpec, Meta, SeekOp, TreeKind};
use mica_storage::paged_btree::PagedBtree;
use mica_storage::txn_pager::TxnPager;
use mica_storage::vfs::MemoryVfs;
use mica_types::{Collation, Value};
use std::time::Instant;

fn random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e3779b97f4a7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}
/// Run with `cargo test --release -p mica-vfs-os --test performance -- --ignored --nocapture`.
/// MemoryVfs, 4096-byte pages, one transaction, 100k rows, 50-byte payloads, seed 123.
#[test]
#[ignore = "release benchmark: 100k-row cursor and mutation workloads"]
fn benchmark_memory_cursors_and_inserts() {
    let mut ids = (0..100_000i64).collect::<Vec<_>>();
    let mut seed = 123;
    for i in (1..ids.len()).rev() {
        ids.swap(i, (random(&mut seed) % (i as u64 + 1)) as usize);
    }
    for shuffled in [false, true] {
        let mut b =
            PagedBtree::new(TxnPager::open(MemoryVfs::new(), "bench", true, 4096, 0, 128).unwrap());
        b.begin_write().unwrap();
        let root = b.create_tree(TreeKind::Table).unwrap();
        let mut c = b.table_cursor(root).unwrap();
        let start = Instant::now();
        for (n, &random_id) in ids.iter().enumerate() {
            let rowid = if shuffled { random_id } else { n as i64 };
            b.table_insert(&mut c, rowid, &[42; 50]).unwrap();
        }
        println!(
            "table_insert_{} {:.3} ms",
            if shuffled { "random" } else { "sequential" },
            start.elapsed().as_secs_f64() * 1000.0
        );
        if !shuffled {
            let mut out = Vec::new();
            let start = Instant::now();
            let mut n = 0;
            let mut valid = b.first(&mut c).unwrap();
            while valid {
                assert_eq!(b.rowid(&mut c).unwrap(), n);
                b.payload(&mut c, &mut out).unwrap();
                assert_eq!(out, [42; 50]);
                n += 1;
                valid = b.next(&mut c).unwrap();
            }
            assert_eq!(n, 100_000);
            println!(
                "table_scan {:.3} ms",
                start.elapsed().as_secs_f64() * 1000.0
            );
            let start = Instant::now();
            for &id in &ids {
                assert!(b.seek_rowid(&mut c, id, SeekOp::Eq).unwrap());
                b.payload(&mut c, &mut out).unwrap();
                assert_eq!(out, [42; 50]);
            }
            println!(
                "table_seek_random {:.3} ms",
                start.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
    let mut b =
        PagedBtree::new(TxnPager::open(MemoryVfs::new(), "index", true, 4096, 0, 128).unwrap());
    b.begin_write().unwrap();
    b.set_meta(Meta::SchemaFormat, 4).unwrap();
    let root = b.create_tree(TreeKind::Index).unwrap();
    let spec = KeySpec {
        fields: vec![KeyField {
            collation: Collation::Binary,
            descending: false,
        }],
    };
    let mut c = b.index_cursor(root, &spec).unwrap();
    for id in 0..100_000 {
        b.index_insert(&mut c, &[Value::text(&format!("key-{id:045}"))], id)
            .unwrap();
    }
    let mut out = Vec::new();
    let start = Instant::now();
    let mut n = 0;
    let mut valid = b.first(&mut c).unwrap();
    while valid {
        b.index_key(&mut c, &mut out).unwrap();
        assert_eq!(out.len(), 1);
        std::hint::black_box(&out);
        n += 1;
        valid = b.next(&mut c).unwrap();
    }
    assert_eq!(n, 100_000);
    println!(
        "index_scan {:.3} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
}
