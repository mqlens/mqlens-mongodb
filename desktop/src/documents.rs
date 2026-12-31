//! The grid of a collection's documents.

use gpui_kit::component::{
    SelectionKey,
    table::{Column, TableDelegate, TableState},
};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, IntoElement, SharedString, Window, div};
use mqlens_core::connect::Page;

pub struct Documents {
    columns: Vec<Column>,
    rows: Vec<Vec<SharedString>>,
    /// One for each row, where what is selected stays so in new rows.
    keys: Vec<u64>,
}

impl Documents {
    pub fn new(page: Page) -> Self {
        Self {
            columns: page
                .columns
                .into_iter()
                // Wide enough for an ObjectId.
                .map(|name| {
                    Column::new(name.clone(), name.clone()).width(if name == "_id" {
                        220.
                    } else {
                        170.
                    })
                })
                .collect(),
            rows: page
                .rows
                .into_iter()
                .map(|row| row.into_iter().map(Into::into).collect())
                .collect(),
            keys: Vec::new(),
        }
    }
}

impl Documents {
    pub fn replace(&mut self, rows: Vec<(u64, Vec<String>)>) {
        let rows = rows.into_iter();
        let rows = rows.map(|(key, row)| (key, row.into_iter().map(Into::into).collect()));
        (self.keys, self.rows) = rows.unzip();
    }

    /// One width for each column.
    pub fn widths(mut self, widths: &[f32]) -> Self {
        let columns = self.columns.into_iter().zip(widths);
        self.columns = columns
            .map(|(column, width)| column.width(*width))
            .collect();
        self
    }
}

impl TableDelegate for Documents {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, ix: usize, _: &App) -> Column {
        self.columns[ix].clone()
    }

    fn row_key(&self, row: usize, _: &App) -> Option<SelectionKey> {
        self.keys.get(row).map(|key| (*key).into())
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div().truncate().child(self.rows[row][column].clone())
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        Some(self.rows[row][column].clone())
    }
}
