//! A query's rows: holding them as they arrive, showing them in the grid,
//! editing a table in place and committing the edits, and exporting them.

pub mod commit;
pub mod export;
pub mod grid_edits;
pub mod result_set;
pub mod results_table;
pub mod row_order;
pub mod table_query;
