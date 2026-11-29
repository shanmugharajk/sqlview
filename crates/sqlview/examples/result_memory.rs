//! How much memory a large result costs, measured the way the app loads it.
//!
//! Loads every row of a query through a real session worker into a real
//! `ResultSet`, then reports the time to first rows, the total time, the
//! result's own size, and how much the process's physical footprint grew.
//!
//! ```sh
//! cargo xtask bench-db
//! cargo run --release -p sqlview --example result_memory -- target/bench/bench.db
//! ```

use std::path::PathBuf;
use std::time::Instant;

use sqlview::database::session_worker::{ExecutionUpdate, SessionHandle};
use sqlview::results::result_set::ResultSet;
use sqlview_driver::{ConnectionConfig, ExecutionEvent, SqliteConfig};

const QUERY: &str = "SELECT * FROM orders";

fn main() {
    let path = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: result_memory <file.db>"),
    );
    let config = ConnectionConfig::Sqlite(SqliteConfig {
        path,
        read_only: true,
    });
    let (mut session, connected) = SessionHandle::connect(config, None);
    connected.recv().expect("worker").expect("connect");

    let footprint_before = physical_footprint_mb();
    let started = Instant::now();
    let mut first_rows_after = None;
    let mut result = ResultSet::default();

    let execution = session.execute(QUERY.into(), usize::MAX);
    for update in execution.updates.iter() {
        match update {
            ExecutionUpdate::Event(ExecutionEvent::ResultStarted { columns, .. }) => {
                result = ResultSet::new(columns);
            }
            ExecutionUpdate::Event(ExecutionEvent::Rows(batch)) => {
                first_rows_after.get_or_insert_with(|| started.elapsed());
                result.append(batch);
            }
            ExecutionUpdate::Event(_) | ExecutionUpdate::Transaction(_) => {}
            ExecutionUpdate::Finished(outcome) => {
                outcome.expect("query");
                break;
            }
        }
    }
    let elapsed = started.elapsed();
    let footprint_growth = physical_footprint_mb() - footprint_before;

    println!("query            {QUERY}");
    println!("rows             {}", result.row_count());
    println!("columns          {}", result.columns.len());
    println!(
        "first rows after {:.1} ms",
        first_rows_after.unwrap_or_default().as_secs_f64() * 1000.0
    );
    println!("all rows after   {:.0} ms", elapsed.as_secs_f64() * 1000.0);
    println!(
        "result size      {:.1} MB",
        result.byte_size() as f64 / 1_048_576.0
    );
    println!("footprint growth {footprint_growth:.1} MB");
}

/// The process's physical footprint, as Activity Monitor's "Memory" column shows it.
fn physical_footprint_mb() -> f64 {
    let mut usage: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    let result = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as i32,
            libc::RUSAGE_INFO_V2,
            (&mut usage as *mut libc::rusage_info_v2).cast(),
        )
    };
    assert_eq!(result, 0, "proc_pid_rusage failed");
    usage.ri_phys_footprint as f64 / 1_048_576.0
}
