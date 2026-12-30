//! The grid of a collection's documents.

use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, IntoElement, SharedString, Window, div};
use mqlens_core::connect::Page;

pub struct Documents {
    columns: Vec<Column>,
    rows: Vec<Vec<SharedString>>,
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
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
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
