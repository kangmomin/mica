//! `mica-slt FILE_OR_DIR...`: runs sqllogictest scripts on Mica (engine label `sqlite`), one fresh
//! in-memory connection per script, and prints one line per script and a total.
#![forbid(unsafe_code)]

use std::process::ExitCode;

use mica_engine::{Connection, Step};
use mica_slt::SltEngine;
use mica_slt::render::render;

struct Mica(Connection);

impl SltEngine for Mica {
    fn statement(&mut self, sql: &str) -> bool {
        let mut rest = sql;
        loop {
            match self.0.prepare(rest) {
                Ok(None) => return true,
                Err(_) => return false,
                Ok(Some((mut st, used))) => {
                    loop {
                        match st.step() {
                            Ok(Step::Row) => {}
                            Ok(Step::Done) => break,
                            Err(_) => return false,
                        }
                    }
                    rest = &rest[used..];
                }
            }
        }
    }

    fn query(&mut self, sql: &str, types: &str) -> Option<Vec<String>> {
        let (mut st, _) = self.0.prepare(sql).ok()??;
        if st.column_count() != types.len() {
            return None;
        }
        let mut out = Vec::new();
        // As upstream: the loop ends at the first step that is not a row, error or not.
        while let Ok(Step::Row) = st.step() {
            for (i, ty) in types.bytes().enumerate() {
                match st.column(i) {
                    Ok(v) => out.push(render(v, ty)),
                    Err(_) => out.push("NULL".to_string()),
                }
            }
        }
        Some(out)
    }
}

fn main() -> ExitCode {
    mica_slt::cli::run("mica-slt", || {
        Connection::open_in_memory()
            .map(Mica)
            .map_err(|e| format!("{e:?}"))
    })
}
