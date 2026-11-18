//! Valid physical layouts cross-checked with SQLite 3.45.1: O2 reports `ok`
//! for full, quick and named-table integrity checks on each of these files.
use mica_engine::{Connection, OpenOptions, Step, Value};
use mica_storage::{
    btree::{Btree, Meta, TreeKind},
    paged_btree::PagedBtree,
    pager::Pager,
    record,
    txn_pager::TxnPager,
    vfs::MemoryVfs,
};
use mica_types::Bytes;

fn text(s: &str, encoding: u32) -> Value {
    if encoding == 1 {
        return Value::text(s);
    }
    let bytes = s
        .encode_utf16()
        .flat_map(|u| {
            if encoding == 2 {
                u.to_le_bytes()
            } else {
                u.to_be_bytes()
            }
        })
        .collect::<Vec<_>>();
    Value::Text(Bytes::from(bytes))
}
fn schema(
    b: &mut PagedBtree<TxnPager<MemoryVfs>>,
    id: i64,
    kind: &str,
    name: &str,
    root: u32,
    sql: &str,
    encoding: u32,
) {
    let mut c = b.table_cursor(1).unwrap();
    let values = [
        text(kind, encoding),
        text(name, encoding),
        text("t", encoding),
        Value::Integer(i64::from(root)),
        text(sql, encoding),
    ];
    let mut bytes = Vec::new();
    record::encode(&values, 4, &mut bytes);
    b.table_insert(&mut c, id, &bytes).unwrap();
}
fn index_page(size: usize, records: &[Vec<Value>]) -> Vec<u8> {
    let mut page = vec![0; size];
    page[0] = 10;
    page[3..5].copy_from_slice(&(records.len() as u16).to_be_bytes());
    let mut top = size;
    for (i, values) in records.iter().enumerate() {
        let mut payload = Vec::new();
        record::encode(values, 4, &mut payload);
        let mut cell = Vec::new();
        record::put_varint(payload.len() as u64, &mut cell);
        cell.extend(payload);
        cell.resize(cell.len().max(4), 0);
        top -= cell.len();
        page[top..top + cell.len()].copy_from_slice(&cell);
        page[8 + i * 2..10 + i * 2].copy_from_slice(&(top as u16).to_be_bytes());
    }
    page[5..7].copy_from_slice(&(top as u16).to_be_bytes());
    page
}
fn check(vfs: MemoryVfs) {
    let before = vfs.file_bytes("format.db").unwrap();
    let db = Connection::open(vfs.clone(), "format.db", OpenOptions::default()).unwrap();
    for sql in [
        "PRAGMA integrity_check",
        "PRAGMA quick_check",
        "PRAGMA integrity_check(t)",
        "PRAGMA quick_check(t)",
    ] {
        let (mut s, _) = db.prepare(sql).unwrap().unwrap();
        assert_eq!(s.step().unwrap(), Step::Row, "{sql}");
        assert_eq!(s.column(0).unwrap().to_owned(), Value::text("ok"), "{sql}");
        assert_eq!(s.step().unwrap(), Step::Done, "{sql}");
    }
    db.close().unwrap();
    assert_eq!(vfs.file_bytes("format.db").unwrap(), before);
}
#[test]
fn utf16_index_order_uses_file_encoding() {
    for encoding in [1, 2, 3] {
        let vfs = MemoryVfs::new();
        let mut b =
            PagedBtree::new(TxnPager::open(vfs.clone(), "format.db", true, 512, 0, 2).unwrap());
        b.begin_write().unwrap();
        let root = b.create_tree(TreeKind::Table).unwrap();
        let index = b.create_tree(TreeKind::Index).unwrap();
        b.set_meta(Meta::SchemaFormat, 4).unwrap();
        b.set_meta(Meta::TextEncoding, encoding).unwrap();
        schema(
            &mut b,
            1,
            "table",
            "t",
            root,
            "CREATE TABLE t(k TEXT NOT NULL)",
            encoding,
        );
        schema(
            &mut b,
            2,
            "index",
            "tk",
            index,
            "CREATE INDEX tk ON t(k)",
            encoding,
        );
        let mut table = b.table_cursor(root).unwrap();
        let mut entries = Vec::new();
        for (i, s) in ["ÿ", "Ā", "a", "😀", "é"].iter().enumerate() {
            let rowid = i as i64 + 1;
            let value = text(s, encoding);
            let mut bytes = Vec::new();
            record::encode(std::slice::from_ref(&value), 4, &mut bytes);
            b.table_insert(&mut table, rowid, &bytes).unwrap();
            entries.push(vec![value, Value::Integer(rowid)]);
        }
        // SQLite BINARY compares byte sequences in the database encoding.
        entries.sort_by(|a, b| match (&a[0], &b[0]) {
            (Value::Text(a), Value::Text(b)) => a.as_bytes().cmp(b.as_bytes()),
            _ => unreachable!(),
        });
        let mut p = b.into_pager();
        p.write(index, &index_page(512, &entries)).unwrap();
        p.commit().unwrap();
        drop(p);
        check(vfs);
    }
}
#[test]
fn without_rowid_records_need_no_integer_suffix() {
    for encoding in [1, 2, 3] {
        let vfs = MemoryVfs::new();
        let mut b =
            PagedBtree::new(TxnPager::open(vfs.clone(), "format.db", true, 512, 0, 2).unwrap());
        b.begin_write().unwrap();
        let root = b.create_tree(TreeKind::Index).unwrap();
        let index = b.create_tree(TreeKind::Index).unwrap();
        b.set_meta(Meta::SchemaFormat, 4).unwrap();
        b.set_meta(Meta::TextEncoding, encoding).unwrap();
        schema(
            &mut b,
            1,
            "table",
            "t",
            root,
            "CREATE TABLE t(k TEXT PRIMARY KEY, v) WITHOUT ROWID",
            encoding,
        );
        schema(
            &mut b,
            2,
            "index",
            "tv",
            index,
            "CREATE INDEX tv ON t(v)",
            encoding,
        );
        let mut p = b.into_pager();
        p.write(
            root,
            &index_page(
                512,
                &[
                    vec![text("a", encoding), text("x", encoding)],
                    vec![text("b", encoding), text("y", encoding)],
                ],
            ),
        )
        .unwrap();
        p.write(
            index,
            &index_page(
                512,
                &[
                    vec![text("x", encoding), text("a", encoding)],
                    vec![text("y", encoding), text("b", encoding)],
                ],
            ),
        )
        .unwrap();
        p.commit().unwrap();
        drop(p);
        check(vfs);
    }
}
#[test]
fn pointer_map_pages_and_overflow_references_are_accounted_for() {
    for size in [512, 4096, 65536] {
        for incremental in [0u32, 1] {
            let vfs = MemoryVfs::new();
            let mut p = TxnPager::open(vfs.clone(), "format.db", true, size, 0, 2).unwrap();
            p.begin_write().unwrap();
            assert_eq!(p.allocate().unwrap(), 1);
            assert_eq!(p.allocate().unwrap(), 2);
            let mut header = p.read(1).unwrap().to_vec();
            header[100] = 13;
            header[105..107].copy_from_slice(&(size as u16).to_be_bytes());
            p.write(1, &header).unwrap();
            let mut b = PagedBtree::new(p);
            let root = b.create_tree(TreeKind::Table).unwrap();
            assert_eq!(root, 3);
            b.set_meta(Meta::SchemaFormat, 4).unwrap();
            b.set_meta(Meta::TextEncoding, 1).unwrap();
            schema(&mut b, 1, "table", "t", root, "CREATE TABLE t(a)", 1);
            let mut c = b.table_cursor(root).unwrap();
            let mut bytes = Vec::new();
            record::encode(&[Value::blob(&vec![0; 5000])], 4, &mut bytes);
            b.table_insert(&mut c, 1, &bytes).unwrap();
            let mut p = b.into_pager();
            let count = p.page_count().unwrap();
            let mut map = vec![0; size];
            map[0] = 1;
            for pg in 4..=count {
                let offset = (pg as usize - 3) * 5;
                map[offset] = if pg == 4 { 3 } else { 4 };
                map[offset + 1..offset + 5]
                    .copy_from_slice(&(if pg == 4 { root } else { pg - 1 }).to_be_bytes());
            }
            p.write(2, &map).unwrap();
            let mut header = p.read(1).unwrap().to_vec();
            header[52..56].copy_from_slice(&root.to_be_bytes());
            header[64..68].copy_from_slice(&incremental.to_be_bytes());
            p.write(1, &header).unwrap();
            p.commit().unwrap();
            drop(p);
            check(vfs);
        }
    }
}
