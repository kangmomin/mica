//! `o2-slt FILE_OR_DIR...`: the sqllogictest runner of `mica-slt` on O2 instead of Mica. Its purpose is to
//! validate the runner: on the corpus it must report what the upstream runner on O2 reports (no failures),
//! so that a `mica-slt` failure is Mica's, not the runner's.

use std::process::ExitCode;

use mica_oracle::{O2, Step};
use mica_slt::SltEngine;
use mica_slt::render::render;

struct O2Engine(O2);

impl SltEngine for O2Engine {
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
                out.push(render(st.column(i), ty));
            }
        }
        Some(out)
    }
}

fn main() -> ExitCode {
    mica_slt::cli::run("o2-slt", || {
        O2::open_in_memory().map(O2Engine).map_err(|e| e.message)
    })
}
