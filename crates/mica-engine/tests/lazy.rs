use mica_engine::{Connection, OpenOptions, ResultCode, Step, Value};
use mica_storage::vfs::MemoryVfs;

#[test]
fn invalid_header_is_deferred_to_database_prepare() {
    let vfs = MemoryVfs::new();
    vfs.set_file_bytes("bad.db", vec![42; 8192]);
    let db = Connection::open(vfs, "bad.db", OpenOptions::default()).unwrap();
    for _ in 0..2 {
        let mut constant = db.prepare("SELECT 1").unwrap().unwrap().0;
        assert_eq!(constant.step().unwrap(), Step::Row);
        assert_eq!(constant.column(0).unwrap().to_owned(), Value::Integer(1));
        let error = db.prepare("SELECT * FROM sqlite_schema").err().unwrap();
        assert_eq!(error.code, ResultCode::NotADb);
        assert_eq!(error.message, "file is not a database");
    }
    db.close().unwrap();
}

#[test]
fn opening_and_constant_queries_leave_new_file_empty() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "new.db", OpenOptions::default()).unwrap();
    let mut constant = db.prepare("SELECT 1").unwrap().unwrap().0;
    assert_eq!(constant.step().unwrap(), Step::Row);
    assert_eq!(vfs.file_bytes("new.db").unwrap(), Vec::<u8>::new());
}
