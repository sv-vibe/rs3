//! A CSV or TSV file as a table.
use gpui_kit::{
    component::{ActiveTheme as _, table::{Column, TableDelegate, TableState}},
    *,
};
use rs3_core::files::Table;
use std::sync::Arc;

pub struct Grid {
    pub table: Arc<Table>,
    columns: usize,
}

impl Grid {
    pub fn new(table: Table) -> Self {
        let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0);
        Self { table: Arc::new(table), columns }
    }

    fn cell(&self, row: usize, column: usize) -> SharedString {
        self.table.rows.get(row).and_then(|row| row.get(column)).cloned().unwrap_or_default().into()
    }
}

/// The first row names the columns, as in the web app.
impl TableDelegate for Grid {
    fn columns_count(&self, _: &App) -> usize {
        self.columns
    }

    fn rows_count(&self, _: &App) -> usize {
        self.table.rows.len().saturating_sub(1)
    }

    fn column(&self, column: usize, _: &App) -> Column {
        let longest = self.table.rows.iter().take(200).filter_map(|row| row.get(column)).map(|cell| cell.chars().take(60).count()).max().unwrap_or(0);
        Column::new(column.to_string(), self.cell(0, column)).width(px((longest as f32 * 8. + 24.).clamp(72., 420.))).movable(false)
    }

    fn render_td(&mut self, row: usize, column: usize, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        div().truncate().text_color(cx.theme().foreground).child(self.cell(row + 1, column).replace(['\n', '\r'], " "))
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        Some(self.cell(row + 1, column))
    }
}
